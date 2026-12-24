import assert from "node:assert/strict";
import test from "node:test";
import { browserPadProfile, nativePadProfile, padButtonLabel, padSystemLabel } from "./padProfiles.ts";
import { claimPad, initialPadOwnership, onlyRealPad, settlePadClaim } from "./padOwnership.ts";

const xbox = { key: "native:1", profile: browserPadProfile("Xbox Wireless Controller (Vendor: 045e Product: 0b13)") };
const playstation = { key: "native:2", profile: browserPadProfile("Wireless Controller (Vendor: 054c Product: 0ce6)") };
const nintendo = { key: "native:3", profile: browserPadProfile("Pro Controller (Vendor: 057e Product: 2009)") };

test("the last distinct pad takes ownership after a short overlap", () => {
  const started = claimPad(initialPadOwnership(), xbox, 100);
  const competing = claimPad(started, playstation, 110);
  assert.equal(competing.owner, xbox);
  assert.equal(settlePadClaim(competing, 139).owner, xbox);
  assert.equal(settlePadClaim(competing, 140).owner, playstation);
  assert.equal(claimPad(competing, xbox, 120).pending, null);
  assert.equal(claimPad(started, nintendo, 150).owner, nintendo);
});

test("the real pad left alone keeps its prompts, a virtual one or two pads don't", () => {
  const real = { id: 1, virtual: false };
  assert.equal(onlyRealPad([real]), real);
  assert.equal(onlyRealPad([{ id: 2, virtual: true }]), undefined);
  assert.equal(onlyRealPad([real, { id: 3 }]), undefined);
  assert.equal(onlyRealPad([]), undefined);
});

test("additional contenders do not prolong the overlap", () => {
  const started = claimPad(initialPadOwnership(), xbox, 100);
  const competing = claimPad(claimPad(started, playstation, 110), nintendo, 135);
  assert.equal(settlePadClaim(competing, 140).owner, nintendo);
  assert.equal(settlePadClaim(initialPadOwnership(), 140).owner, null);
});

test("the 8BitDo USB identity overrides its generic Xbox name", () => {
  const controller = browserPadProfile("Controller XBOX 360 per Windows (Vendor: 2dc8 Product: 310a)");
  assert.deepEqual(controller, { family: "xbox", model: "8bitdo-ultimate-2c-wireless", home: "generic" });
  assert.equal(padSystemLabel(controller, "view"), "−");
  assert.equal(padSystemLabel(controller, "menu"), "+");
  assert.equal(padButtonLabel(controller.family, "a"), "A");
});

test("each profile labels the physical location used by standard mapping", () => {
  assert.deepEqual(["a", "b", "x", "y", "lb", "rb", "lt", "rt", "r3"].map((button) =>
    padButtonLabel(nintendo.profile.family, button)), ["B", "A", "Y", "X", "L", "R", "ZL", "ZR", "R"]);
  assert.equal(padButtonLabel(playstation.profile.family, "r3"), "R3");
  assert.equal(padButtonLabel(xbox.profile.family, "r3"), "RS");
  assert.equal(browserPadProfile("HID Controller").home, "generic");
  assert.equal(xbox.profile.home, "xbox");
});

test("virtual Xbox layouts keep the generic Home mark", () => {
  const summary = { id: 3, name: "Steam Virtual Gamepad", vendorId: 0x045e, productId: null, family: "xbox", model: "steam-virtual", virtual: true };
  assert.equal(nativePadProfile(summary).home, "generic");
  assert.equal(nativePadProfile({ ...summary, model: "xbox-one", virtual: false }).home, "xbox");
});
