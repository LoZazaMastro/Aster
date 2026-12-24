import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

const read = file => readFileSync(new URL(file, import.meta.url), "utf8").replaceAll("\r", "");
function section(file, from, until) {
  const src = read(file);
  const a = src.indexOf(from), b = until ? src.indexOf(until, a) : src.length;
  assert.ok(a >= 0 && b > a, from);
  return src.slice(a, b);
}
const marks = "./components/EmulationConsoleMark.tsx";
const body = [
  section("./components/EmulatorNativeSettings.tsx", "export const CORE_NAMES", "const coreName"),
  section(marks, "const consoleNames", "/** Console ids"),
  section(marks, "export const emulationConsoleName", "export function hasEmulationConsoleWordmark"),
  section("./emulator.ts", "function retroArchCoreSlots", "export function withRetroArchCore"),
  section("./emulatorLabel.ts", "type Labelled"),
  "({ emulatorProfileLabel, byEmulatorLabel, retroArchWindowLabel })",
].join("\n").replace(/^export /gm, "");
const { emulatorProfileLabel: label, byEmulatorLabel: compare, retroArchWindowLabel: caption } =
  runInNewContext(stripTypeScriptTypes(body), {});
const ra = (platform, core) => ({
  id: platform, name: "RetroArch", preset: "retroarch", platform, arguments: ["-L", "C:\\cores\\" + core + ".dll", "{rom}"],
});
const n64 = ra("n64", "mupen64plus_next_libretro");
const snes = ra("snes", "snes9x_libretro");
const dolphin = { id: "gc", name: "Dolphin", preset: "dolphin", arguments: [] };

test("the console includes its core exactly once", () => {
  assert.equal(label(n64), "RetroArch - Nintendo 64 - Mupen64Plus-Next");
  assert.equal(label(ra("fbneo", "fbneo_libretro")), "RetroArch - Arcade (FinalBurn Neo)");
  assert.equal(label(ra("scummvm", "scummvm_libretro")), "RetroArch - ScummVM");
  assert.equal(label(ra("n64", "64_libretro")), "RetroArch - Nintendo 64 - 64");
  assert.equal(label(dolphin), "Dolphin");
});
test("use the final static core, excluding arguments after -- and file placeholders", () => {
  const p = { ...snes, arguments: ["-L", "other.dll", "--libretro=folder/SNES9X_LIBRETRO.DLL", "--", "-L", "wrong.dll"] };
  assert.equal(label(p), "RetroArch - Super Nintendo Entertainment System - Snes9x");
  assert.equal(label({ ...n64, arguments: ["--libretro={romDir}/a.dll"] }), "RetroArch - Nintendo 64");
});
test("display sorting preserves profile identities and original order", () => {
  const profiles = Object.freeze([snes, dolphin, n64]);
  assert.deepEqual([...profiles].sort(compare).map(p => p.id), ["gc", "n64", "snes"]);
  assert.deepEqual(profiles.map(p => p.id), ["snes", "gc", "n64"]);
});
test("a change of window or profile cannot inherit a different core", () => {
  const game = { id: "custom:emu-1", emulationProfileId: "n64", emulationPlatform: "n64" };
  const entry = { gameId: game.id, title: "RetroArch 1.20.0 - Sample", windows: 1 };
  const profiles = [snes, n64, dolphin];
  assert.equal(caption(entry, game, profiles), label(n64));
  assert.equal(caption({ ...entry, title: "retroarch.exe" }, game, profiles), label(n64));
  assert.equal(caption({ ...entry, gameId: "custom:emu-2" }, game, profiles), undefined);
  assert.equal(caption(entry, { ...game, emulationProfileId: "snes" }, profiles), undefined);
  assert.equal(caption(entry, game, []), undefined);
  assert.equal(caption(entry, { ...game, emulationProfileId: null }, profiles), undefined);
  assert.equal(caption(entry, { ...game, emulationProfileId: "gc" }, profiles), undefined);
  for (const change of [{ ownerHandle: 4 }, { windows: 2 }, { title: "RetroArch Error" }, { title: "Choose folder" }])
    assert.equal(caption({ ...entry, ...change }, game, profiles), undefined);
});
test("the three setup lists and window manager display named profiles without disk lookups", () => {
  const dashboard = read("./components/WindowDashboard.tsx");
  assert.match(dashboard, /retroArchWindowLabel\(current, game, profiles\)/);
  assert.doesNotMatch(dashboard, /emulatedGameSettings\(/);
  assert.match(dashboard, /<ScrollingText text=\{retroArch\}/);
  const choices = read("./components/EmulatedGameSettings.tsx") + read("./components/EmulatorProfiles.tsx");
  assert.equal([...choices.matchAll(/\[\.\.\.profiles\]\.sort\(byEmulatorLabel\)/g)].length, 3);
});
