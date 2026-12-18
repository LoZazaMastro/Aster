import { notify } from "./notifications";
import { nativePadProfile, type ControllerBattery, type NativePad, type NativePadState } from "./padProfiles";

/**
 * Request 105: a controller that connects to Aster gets a six-second notice with its Home button and
 * its battery. Those already on while Aster loads are announced half a second after the loading ends.
 */
/** Three seconds, then twice that (Andrea, 9 Dec). */
const NOTICE_MS = 6000;
const AFTER_LOADING_MS = 500;
/** A controller that has just connected may report its battery a moment later. */
const BATTERY_WAIT_MS = 1500;

const known = new Set<number>();
const charging = new Map<number, boolean>();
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
  if (!pad) return;
  if (!powerChange) lastAnnounced = Date.now();
  notify({ key: "Controller connected" }, "info", "system", false, {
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
  for (const id of [...known]) {
    if (latest.has(id)) continue;
    known.delete(id);
    charging.delete(id);
    const timer = waiting.get(id);
    if (timer !== undefined) window.clearTimeout(timer);
    waiting.delete(id);
  }
  for (const pad of pads) {
    if (!known.has(pad.id)) {
      known.add(pad.id);
      if (ready) waiting.set(pad.id, window.setTimeout(() => announce(pad.id), BATTERY_WAIT_MS));
      else waiting.set(pad.id, -1);
    }
    // Do not infer a cable edge from an unknown reading or from another controller's slot.
    const battery = pad.battery;
    if (battery?.kind === "charging" || battery?.kind === "percent") {
      const current = battery.kind === "charging" || (battery.kind === "percent" && battery.charging);
      const previous = charging.get(pad.id);
      charging.set(pad.id, current);
      if (ready && !waiting.has(pad.id) && previous !== undefined && current !== previous) {
        changes.add(pad.id);
        announce(pad.id, false, true);
      }
    }
    // Waiting only for the battery: announce as soon as it is known.
    if (waiting.has(pad.id) && batteryKnown(pad.battery)) {
      changes.add(pad.id);
      if (ready) announce(pad.id);
    }
  }
  return changes;
}

/** Aster has finished loading: the controllers that were already on are announced half a second later. */
export function controllerNoticesReady() {
  if (ready || readyTimer !== undefined) return;
  readyTimer = window.setTimeout(() => {
    ready = true;
    for (const id of [...waiting.keys()]) announce(id, true);
  }, AFTER_LOADING_MS);
}
