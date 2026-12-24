import test from "node:test";
import assert from "node:assert/strict";
import { HOME_BUTTONS, homeButtonsDown, homeShortcutIndex, chordOwnsInput } from "./homeShortcut.ts";

test("disabled or invalid replacements preserve Home", () => {
  for (const index of [undefined, -1, 0, 1.5, 6, NaN]) {
    assert.equal(homeShortcutIndex(index), 0);
    assert.ok(homeButtonsDown(index, false, button => button === 16));
    assert.equal(chordOwnsInput(index, true, false, () => true), false);
  }
});

test("each shortcut releases physical Home and owns both buttons until fully released", () => {
  const pairs = [[8, 9], [8, 10], [8, 11], [9, 10], [9, 11]];
  assert.equal(HOME_BUTTONS.length, pairs.length + 1);
  for (const [i, pair] of pairs.entries()) {
    for (const touchpad of [true, false]) {
      const both = pair.map(button => button === 8 && touchpad ? 17 : button);
      const index = i + 1;
      assert.ok(homeButtonsDown(index, touchpad, button => both.includes(button)));
      assert.ok(!homeButtonsDown(index, touchpad, button => button === 16));
      for (const key of both) {
        const pressed = button => button === key;
        assert.ok(!homeButtonsDown(index, touchpad, pressed));
        assert.ok(!chordOwnsInput(index, false, touchpad, pressed));
        assert.ok(chordOwnsInput(index, true, touchpad, pressed));
      }
      assert.ok(!chordOwnsInput(index, true, touchpad, () => false));
    }
  }
});
