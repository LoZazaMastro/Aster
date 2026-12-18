export type PadFamily = "xbox" | "playstation" | "nintendo" | "generic";

export type PadModel =
  | "xbox360" | "xbox-one"
  | "dualshock3" | "dualshock4" | "dualsense"
  | "switch-pro" | "switch2-pro" | "switch-joycon-left" | "switch-joycon-right" | "switch-joycon-pair"
  | "8bitdo-ultimate-2c-wireless" | "steam-virtual";

export type PadProfile = {
  family: PadFamily;
  model: PadModel | null;
  home: "generic" | "playstation" | "xbox";
};

export type ControllerBattery =
  | { kind: "unknown" | "wired" | "noBattery" }
  | { kind: "charging"; source: "windowsGamingInput" | "sdl" }
  | { kind: "level"; level: "empty" | "low" | "medium" | "full"; source: "xinput" }
  | { kind: "percent"; percent: number; charging: boolean; source: "windowsGamingInput" | "windowsBluetooth" | "sdl" };

export type NativePad = {
  id: number;
  name: string | null;
  vendorId: number | null;
  productId: number | null;
  family: PadFamily;
  model: PadModel | null;
  virtual: boolean;
  battery?: ControllerBattery;
};

export type NativePadState = {
  sequence: number;
  activitySequence: number;
  activityAtUnixMs: number | null;
  available: boolean;
  activeId: number | null;
  pads: NativePad[];
};

export const genericPad: PadProfile = { family: "generic", model: null, home: "generic" };

function profile(family: PadFamily, model: PadModel | null, xboxHardware = false): PadProfile {
  return { family, model, home: family === "playstation" ? "playstation" : xboxHardware ? "xbox" : "generic" };
}

export function nativePadProfile(pad: NativePad): PadProfile {
  return profile(pad.family, pad.model, pad.family === "xbox" && pad.vendorId === 0x045e && !pad.virtual);
}

function hardwareId(name: string, field: "vendor" | "product") {
  const match = new RegExp(`\\b${field}:?\\s*([0-9a-f]{4})\\b`, "i").exec(name);
  return match ? Number.parseInt(match[1], 16) : null;
}

export function browserPadProfile(id: string): PadProfile {
  const vendor = hardwareId(id, "vendor");
  const product = hardwareId(id, "product");
  if (vendor === 0x2dc8 && (product === 0x310a || product === 0x301b) || /8bitdo.*ultimate\s+2c\s+wireless/i.test(id)) {
    return profile("xbox", "8bitdo-ultimate-2c-wireless");
  }
  if (vendor === 0x054c || /dualsense|dualshock|playstation|sony.*controller/i.test(id)) {
    if (product === 0x0268 || /dualshock\s*3|playstation\(r\)3/i.test(id)) return profile("playstation", "dualshock3");
    if (product === 0x05c4 || product === 0x09cc || product === 0x0ba0 || /dualshock\s*4/i.test(id)) {
      return profile("playstation", "dualshock4");
    }
    const dualsense = product === 0x0ce6 || product === 0x0df2 || product === 0x0e5f || /dualsense/i.test(id);
    return profile("playstation", dualsense ? "dualsense" : null);
  }
  if (vendor === 0x057e || /nintendo|switch.*pro|joy-con/i.test(id)) {
    if (product === 0x2069 || /switch\s*2.*pro/i.test(id)) return profile("nintendo", "switch2-pro");
    if (product === 0x2006 || /joy-con\s*\(l\)/i.test(id)) return profile("nintendo", "switch-joycon-left");
    if (product === 0x2007 || /joy-con\s*\(r\)/i.test(id)) return profile("nintendo", "switch-joycon-right");
    if (product === 0x2009 || /switch.*pro/i.test(id)) return profile("nintendo", "switch-pro");
    if (/joy-con/i.test(id)) return profile("nintendo", "switch-joycon-pair");
  }
  if (vendor === 0x045e || /xbox|xinput/i.test(id)) {
    const explicitXboxModel = /xbox (?:wireless|one|series|elite)/i.test(id);
    return profile("xbox", /360/i.test(id) ? "xbox360" : explicitXboxModel ? "xbox-one" : null,
      vendor === 0x045e || vendor === null && explicitXboxModel);
  }
  return genericPad;
}

const xboxLabels = {
  a: "A", b: "B", x: "X", y: "Y", lb: "LB", rb: "RB", lt: "LT", rt: "RT", r3: "RS", l3: "LS",
};
const nintendoLabels = {
  a: "B", b: "A", x: "Y", y: "X", lb: "L", rb: "R", lt: "ZL", rt: "ZR", r3: "R", l3: "L",
};
const playstationLabels = {
  a: "×", b: "○", x: "□", y: "△", lb: "L1", rb: "R1", lt: "L2", rt: "R2", r3: "R3", l3: "L3",
};

export function padButtonLabel(family: PadFamily, button: keyof typeof xboxLabels) {
  switch (family) {
    case "nintendo": return nintendoLabels[button];
    case "playstation": return playstationLabels[button];
    default: return xboxLabels[button];
  }
}

export function padSystemLabel({ family, model }: PadProfile, button: "view" | "menu") {
  if (family === "nintendo" || model === "8bitdo-ultimate-2c-wireless") return button === "view" ? "−" : "+";
}
