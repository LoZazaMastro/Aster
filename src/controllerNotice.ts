import { notify } from "./notifications";
import { nativePadProfile, type ControllerBattery, type NativePad, type NativePadState } from "./padProfiles";

/** The Home button and battery stay visible for six seconds on connection. */
const NOTICE_MS = 6000;
const AFTER_LOADING_MS = 500;
/** A controller that has just connected may report its battery a moment later. */
const BATTERY_WAIT_MS = 1500;

const RECONNECT_GRACE_MS = 6000;
const POWER_SETTLE_MS = 2500;
const OVERLAP_MS = 2500;
type Connection = {
  pad: NativePad;
  announced: boolean;
  missingSince?: number;
  charging?: boolean;
  powerTimer?: number;
  overlap?: boolean;
  resumeUntil?: number;
  batteryDue?: number;
};
const known = new Map<number, Connection>();
// SDL instance IDs change on reconnect. A model match is only a hint for
// announcements: never combine two controllers in the input or battery list.
function sameModel(a: NativePad, b: NativePad) {
  const left = a.name?.trim().toLowerCase() || "";
  const right = b.name?.trim().toLowerCase() || "";
  if (left !== right || a.family !== b.family || (a.model && b.model && a.model !== b.model)) return false;
  if (left) {
    return (!a.vendorId || !b.vendorId || a.vendorId === b.vendorId)
      && (!a.productId || !b.productId || a.productId === b.productId);
  }
  return (a.vendorId || 0) === (b.vendorId || 0) && (a.productId || 0) === (b.productId || 0);
}
function chargingState({ battery }: NativePad) {
  if (battery?.kind === "charging") return true;
  return battery?.kind === "percent" ? battery.charging : undefined;
}
let sequence = -1;
const waiting = new Map<number, number>();
let latest = new Map<number, NativePad>();
/** When the last controller notice was shown (Date.now()), so pairing can leave the announcement to it. */
let lastAnnounced = 0;
/** Whether a controller notice has been shown since `since` (Date.now()). */
export const controllerAnnouncedSince = (since: number) => lastAnnounced >= since;
let ready = false;
let readyTimer: number | undefined;

const batteryKnown = (battery: ControllerBattery | undefined) => !!battery && battery.kind !== "unknown";

/** `atStartup`: already on while Aster loaded, so no Windows sound marked it: the notice plays the theme's
 *  controller sound. A controller connected later is marked by Windows' device sound (Aster's own while it
 *  runs, request 106), so its notice stays quiet. */
function announce(id: number, atStartup = false, powerChange = false) {
  const timer = waiting.get(id);
  if (timer !== undefined) window.clearTimeout(timer);
  waiting.delete(id);
  const pad = latest.get(id);
  const connection = known.get(id);
  if (!pad || !connection) return;
  connection.announced = true;
  connection.overlap = false;
  if (!powerChange) lastAnnounced = Date.now();
  notify({ key: powerChange ? "Controller" : "Controller connected" }, "info", "system", false, {
    controller: { padId: pad.id, profile: nativePadProfile(pad), battery: pad.battery ?? { kind: "unknown" } },
    duration: NOTICE_MS, eventId: `controller-connected:${id}`, kind: "controller", silent: !atStartup,
  });
}

/** Every inventory the native side sends: a new physical controller is announced, now or once Aster is ready. */
export function controllersChanged(state: NativePadState) {
  const changes = new Set<number>();
  if (!state.available || state.sequence <= sequence) return changes;
  sequence = state.sequence;
  const pads = state.pads.filter((pad) => !pad.virtual);
  latest = new Map(pads.map((pad) => [pad.id, pad]));
  const now = Date.now();
  for (const [id, seen] of known) {
    if (latest.has(id) && seen.missingSince === undefined) continue;
    if (seen.missingSince === undefined) {
      seen.missingSince = now;
      const timer = waiting.get(id);
      if (timer !== undefined) window.clearTimeout(timer);
      waiting.delete(id);
      window.clearTimeout(seen.powerTimer);
      seen.powerTimer = undefined;
    }
    if (seen.overlap || now - seen.missingSince >= RECONNECT_GRACE_MS) known.delete(id);
  }
  for (const pad of pads) {
    let seen = known.get(pad.id);
    // SDL can assign a new instance ID when a receiver briefly loses its signal.
    // Only reclaim absent slots. Two identical pads can be connected together.
    if (!seen || seen.overlap) {
      for (const [id, other] of known) {
        if (other.missingSince === undefined || latest.has(id)) continue;
        if (!sameModel(pad, other.pad)) continue;
        window.clearTimeout(waiting.get(pad.id));
        waiting.delete(pad.id);
        known.delete(id);
        seen = other;
        known.set(pad.id, other);
        break;
      }
    }
    if (!seen || (!seen.announced && seen.missingSince !== undefined)) {
      // Wired and wireless endpoints may coexist briefly. Give the first
      // endpoint time to disappear before reporting a second physical pad.
      const overlap = [...known].some(([id, other]) => id !== pad.id && latest.has(id) && sameModel(pad, other.pad));
      // Reassigning an SDL ID must not restart the battery wait forever.
      const batteryDue = seen?.batteryDue ?? now + BATTERY_WAIT_MS;
      seen = { pad, announced: false, overlap, batteryDue };
      known.set(pad.id, seen);
      if (ready) waiting.set(pad.id, window.setTimeout(() => announce(pad.id), overlap ? OVERLAP_MS : Math.max(0, batteryDue - now)));
      else waiting.set(pad.id, -1);
    }
    if (seen.missingSince !== undefined) {
      seen.missingSince = undefined;
      seen.charging = undefined;
      seen.resumeUntil = now + BATTERY_WAIT_MS;
      changes.add(pad.id);
    }
    seen.pad = pad;
    const power = chargingState(pad);
    if (power === undefined || power === seen.charging || !seen.announced || seen.charging === undefined) {
      window.clearTimeout(seen.powerTimer);
      seen.powerTimer = undefined;
      if (power !== undefined) seen.charging = power;
    } else if (seen.powerTimer === undefined) {
      const current = seen;
      current.powerTimer = window.setTimeout(() => {
        current.powerTimer = undefined;
        if (latest.has(pad.id) && chargingState(current.pad) === power) {
          current.charging = power;
          announce(pad.id, false, true);
        }
      }, POWER_SETTLE_MS);
    }
    // Suppress a separate low-battery alert while the first reading catches up.
    if (waiting.has(pad.id) || (seen.resumeUntil !== undefined && now <= seen.resumeUntil)) {
      changes.add(pad.id);
    }
    if (pad.battery?.kind === "percent") seen.resumeUntil = undefined;
    if (ready && waiting.has(pad.id) && !seen.overlap && batteryKnown(pad.battery)) announce(pad.id);
  }
  return changes;
}

/** Aster has finished loading: the controllers that were already on are announced half a second later. */
export function controllerNoticesReady() {
  if (ready || readyTimer !== undefined) return;
  readyTimer = window.setTimeout(() => {
    ready = true;
    for (const id of [...waiting.keys()]) {
      if (known.get(id)?.overlap) waiting.set(id, window.setTimeout(() => announce(id, true), OVERLAP_MS));
      else announce(id, true);
    }
  }, AFTER_LOADING_MS);
}
