import assert from "node:assert/strict";
import test from "node:test";
import { configuredEmulationRoots } from "./emulationCatalog.ts";

test("adding consoles uses the saved roots without changing the user's folder list", () => {
  const roots = ["F:/Emulation", "f:\\emulation\\", "G:/Games"];
  const saved = { roots, reviewedRoots: ["X:/Old"] };
  assert.deepEqual(configuredEmulationRoots(saved, [{ folder: "Y:/Games" }]), ["F:/Emulation", "G:/Games"]);
  assert.equal(roots.length, 3);
});

test("legacy profiles share a ROMs root without expanding unrelated folders", () => {
  assert.deepEqual(configuredEmulationRoots({ roots: [], reviewedRoots: ["D:/Retro"] }), ["D:/Retro"]);
  assert.deepEqual(configuredEmulationRoots(undefined, [
    { discoveredFolder: "F:\\Emulation\\roms\\snes" },
    { folder: "F:/Emulation/ROMS/nes" },
    { folder: "D:/Collections/Handhelds" },
  ]), ["F:\\Emulation\\roms", "D:/Collections/Handhelds"]);
});

test("empty or removed libraries never reuse stale or default locations", () => {
  assert.deepEqual(configuredEmulationRoots(), []);
  assert.deepEqual(configuredEmulationRoots({ roots: ["F:/Emulation"], reviewedRoots: ["D:/Old"], libraryRemoved: true }), []);
});
