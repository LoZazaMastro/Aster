import assert from "node:assert/strict";
import test from "node:test";
import { applyControllerBatteries, controllerBatteriesSnapshot } from "./controllerBatteryState.ts";
import { nativePadProfile } from "./padProfiles.ts";

test("warns at 20% per physical connection, and re-arms only after a higher reading", () => {
  const reported = (percent, charging = false) => ({ kind: "percent", percent, charging, source: "windowsGamingInput" });
  const pad = (id, battery, props) => ({
    id, name: null, family: "generic", model: null, vendorId: null, productId: null, virtual: false, battery, ...props,
  });
  const report = (sequence, ...pads) => applyControllerBatteries({
    sequence, activitySequence: 0, activityAtUnixMs: null, available: true, activeId: null, pads,
  }, nativePadProfile);

  const ids = (alerts) => alerts.map(({ id, player }) => [id, player]);

  assert.deepEqual(report(1, pad(1, reported(21)), pad(2, { kind: "unknown" })), []);
  assert.deepEqual(ids(report(2,
    pad(1, reported(20.9)),
    pad(2, { kind: "level", level: "empty", source: "xinput" }),
    pad(3, reported(4), { virtual: true }),
  )), [[1, 1]]);
  assert.deepEqual(report(3, pad(1, reported(20)), pad(2, reported(5, true))), []);
  assert.deepEqual(report(4, pad(1, reported(24.9)), pad(2, { kind: "charging", source: "windowsGamingInput" })), []);
  assert.deepEqual(report(5, pad(1, reported(20)), pad(2, { kind: "wired" })), []);
  assert.deepEqual(report(4, pad(1, reported(90)), pad(2, reported(3))), []);
  assert.deepEqual(report(6, pad(1, { kind: "unknown" }), pad(2, { kind: "wired" })), []);
  assert.deepEqual(report(7, pad(1, reported(20)), pad(2, { kind: "wired" })), []);
  assert.deepEqual(report(8, pad(1, reported(25, true)), pad(2, { kind: "wired" })), []);
  assert.deepEqual(ids(report(9, pad(1, reported(0)), pad(2, reported(3)))), [[1, 1], [2, 2]]);
  assert.deepEqual(report(10, pad(2, reported(3))), []);
  assert.deepEqual(controllerBatteriesSnapshot().map(({ id, player }) => [id, player]), [[2, 1]]);
  assert.deepEqual(ids(report(11, pad(2, reported(3)), pad(4, reported(20)))), [[4, 2]]);
  assert.deepEqual(controllerBatteriesSnapshot().map(({ id, player }) => [id, player]), [[2, 1], [4, 2]]);

  const anonymousXbox = pad(5, reported(80), { family: "xbox" });
  assert.deepEqual(report(12, anonymousXbox), []);
  assert.equal(controllerBatteriesSnapshot()[0].profile.home, "generic");
  assert.deepEqual(report(13, { ...anonymousXbox, vendorId: 0x045e }), []);
  assert.equal(controllerBatteriesSnapshot()[0].profile.home, "xbox");
});
