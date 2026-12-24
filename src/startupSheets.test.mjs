import assert from "node:assert/strict";
import test from "node:test";
import { padShortcutsNoteWantsTurn } from "./padShortcutsNote.ts";
import { STARTUP_SHEETS, startupSheetInTurn } from "./startupSheets.ts";

test("the sheets open in one order: controller permission, Steam, Xbox saves, controller shortcuts, save choice", () => {
  assert.deepEqual([...STARTUP_SHEETS], ["setup-pad-permission", "steam-qr-offer", "xbox-sign-in-offer", "xbox-saves", "pad-shortcuts", "save-conflict"]);
});

test("with nothing waiting, no sheet has the turn", () => {
  assert.equal(startupSheetInTurn([]), undefined);
});

test("the turn follows the order, not the moment each sheet asked", () => {
  assert.equal(startupSheetInTurn(["save-conflict", "pad-shortcuts", "steam-qr-offer", "setup-pad-permission"]), "setup-pad-permission");
  assert.equal(startupSheetInTurn(["save-conflict", "pad-shortcuts", "steam-qr-offer"]), "steam-qr-offer");
});

test("the controller shortcuts wait for the Steam offer and open when it is gone", () => {
  assert.equal(startupSheetInTurn(["pad-shortcuts", "steam-qr-offer"]), "steam-qr-offer");
  assert.equal(startupSheetInTurn(["pad-shortcuts"]), "pad-shortcuts");
});

test("without a Steam offer the controller shortcuts still wait for the controller permission", () => {
  assert.equal(startupSheetInTurn(["pad-shortcuts", "setup-pad-permission"]), "setup-pad-permission");
});

test("a save choice waits for the controller shortcuts", () => {
  assert.equal(startupSheetInTurn(["save-conflict", "pad-shortcuts"]), "pad-shortcuts");
  assert.equal(startupSheetInTurn(["save-conflict"]), "save-conflict");
});

test("the controller shortcuts ask for their turn only when they can open at once", () => {
  const due = { due: true, ready: true, blocked: false, open: false };
  assert.equal(padShortcutsNoteWantsTurn(due), true);
  assert.equal(padShortcutsNoteWantsTurn({ ...due, ready: false }), false);
  assert.equal(padShortcutsNoteWantsTurn({ ...due, blocked: true }), false);
});

test("a new install, or a PC that has seen them, never asks", () => {
  assert.equal(padShortcutsNoteWantsTurn({ due: false, ready: true, blocked: false, open: false }), false);
});

test("the open sheet keeps its turn until it closes, whatever starts behind it", () => {
  assert.equal(padShortcutsNoteWantsTurn({ due: false, ready: true, blocked: true, open: true }), true);
  assert.equal(padShortcutsNoteWantsTurn({ due: false, ready: true, blocked: true, open: false }), false);
});
